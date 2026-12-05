//! A temporary playback snapshot for auditioning alternate takes inside a selection.

use super::{TimeCtx, split_clip, split_fades};
use crate::cmd::{bad, range_param, track_param};
use crate::{Engine, Result};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipId, Session, Track, TrackId, TrackKind};
use soundcraft_time::Range;
use std::sync::Arc;

const CMD: &str = "track.playlist_cycle_range";
const AUDITION: &str = "track.playlist_audition";

pub(crate) struct RangePreview {
    revision: u64,
    track: TrackId,
    range: Option<Range>,
    playlist: usize,
    name: String,
    session: Arc<Session>,
}

impl Engine {
    fn current_range_preview(&self) -> Option<&RangePreview> {
        self.playlist_range_preview.as_ref().filter(|preview| preview.revision == self.revision && !self.transport.recording)
    }

    /// Current playback snapshot for alternate audition, when it still matches the document.
    pub fn playlist_range_playback(&self) -> Option<Arc<Session>> {
        self.current_range_preview().map(|preview| Arc::clone(&preview.session))
    }

    pub fn playlist_range_name(&self) -> Option<&str> {
        self.current_range_preview().map(|preview| preview.name.as_str())
    }

    pub fn cancel_playlist_range_preview(&mut self) -> bool {
        self.playlist_range_preview.take().is_some()
    }

    /// Hand the playback host a temporary session unrelated to an alternate take in the edit
    /// document. Scene sketches use this so cell launches never add timeline clips.
    pub(crate) fn set_scene_preview(&mut self, track: TrackId, name: String, session: Session) {
        self.playlist_range_preview =
            Some(RangePreview { revision: self.revision, track, range: None, playlist: 0, name, session: Arc::new(session) });
    }

    pub fn auditioning_playlist(&self, track: TrackId, playlist: usize) -> bool {
        self.current_range_preview().is_some_and(|preview| preview.track == track && preview.playlist == playlist && preview.range.is_none())
    }
}

pub(crate) fn audition(engine: &mut Engine, params: &Value) -> Result<Value> {
    if engine.transport.recording {
        return Err(bad(AUDITION, "stop recording before auditioning takes"));
    }
    let id = track_param(engine, AUDITION, params, "track")?.ok_or_else(|| bad(AUDITION, "`track` required"))?;
    let playlist = params
        .get("playlist")
        .and_then(Value::as_u64)
        .and_then(|index| usize::try_from(index).ok())
        .ok_or_else(|| bad(AUDITION, "give an alternate playlist index"))?;
    if engine.auditioning_playlist(id, playlist) {
        engine.cancel_playlist_range_preview();
        return Ok(json!({"track": id, "playlist": playlist, "auditioning": false}));
    }
    let mut snapshot = engine.session().clone();
    let track = snapshot
        .track_mut(id)
        .filter(|track| track.kind == TrackKind::Audio && track.active_playlist != playlist)
        .ok_or_else(|| bad(AUDITION, "choose an alternate playlist on an audio track"))?;
    let take = track.playlists.get_mut(playlist).ok_or_else(|| bad(AUDITION, "the alternate playlist is unavailable"))?;
    let name = take.name.clone();
    let clips = std::mem::take(&mut take.clips);
    track.playlist_mut().ok_or_else(|| bad(AUDITION, "the main playlist is unavailable"))?.clips = clips;
    engine.playlist_range_preview =
        Some(RangePreview { revision: engine.revision, track: id, range: None, playlist, name, session: Arc::new(snapshot) });
    Ok(json!({"track": id, "playlist": playlist, "auditioning": true}))
}

pub(crate) fn cycle(engine: &mut Engine, params: &Value) -> Result<Value> {
    if engine.transport.recording {
        return Err(bad(CMD, "stop recording before auditioning takes"));
    }
    let range = range_param(engine, CMD, params)?;
    if range.is_empty() {
        return Err(bad(CMD, "select an audio range to audition"));
    }
    let forward = match params.get("direction").map(Value::as_str) {
        None | Some(Some("next")) => true,
        Some(Some("previous")) => false,
        _ => return Err(bad(CMD, "`direction` must be next or previous")),
    };
    let id = track_param(engine, CMD, params, "track")?
        .or_else(|| engine.target_tracks().first().copied())
        .ok_or_else(|| bad(CMD, "select an audio track"))?;
    let session = engine.session();
    let track = session.track(id).filter(|track| track.kind == TrackKind::Audio).ok_or_else(|| bad(CMD, "choose an audio track"))?;
    let current = engine.current_range_preview().filter(|preview| preview.track == id && preview.range == Some(range));
    let start = current.map_or(track.active_playlist, |preview| preview.playlist);
    let playlist = adjacent(track, start, range, forward).ok_or_else(|| bad(CMD, "no alternate takes intersect the selection"))?;
    let name = track.playlists[playlist].name.clone();
    let original = playlist == track.active_playlist;
    engine.playlist_range_preview = if original {
        None
    } else {
        let snapshot = preview_session(session, id, playlist, range).ok_or_else(|| bad(CMD, "the playlist is unavailable"))?;
        Some(RangePreview { revision: engine.revision, track: id, range: Some(range), playlist, name: name.clone(), session: Arc::new(snapshot) })
    };
    Ok(json!({"track": id, "playlist": playlist, "name": name, "original": original}))
}

fn adjacent(track: &Track, from: usize, range: Range, forward: bool) -> Option<usize> {
    let count = track.playlists.len();
    if from >= count {
        return None;
    }
    (1..count)
        .map(|step| if forward { (from + step) % count } else { (from + count - step) % count })
        .find(|&index| index == track.active_playlist || track.playlists[index].clips_in(range).any(Clip::is_audio))
}

fn preview_session(session: &Session, id: TrackId, playlist: usize, range: Range) -> Option<Session> {
    let track = session.track(id)?;
    let alternate = track.playlists.get(playlist)?;
    let mut snapshot = session.clone();
    let mut clips = Vec::new();
    let time = TimeCtx::of(session);
    for clip in track.clips() {
        if !clip.range().overlaps(&range) {
            clips.push(clip.clone());
            continue;
        }
        if let Some((left, _)) = split_at(clip, range.start, &mut snapshot, time) {
            clips.push(left);
        }
        if let Some((_, right)) = split_at(clip, range.end, &mut snapshot, time) {
            copy_fragment_effects(session, &mut snapshot, clip.id, right.id);
            clips.push(right);
        }
    }
    for original in alternate.clips_in(range).filter(|clip| clip.is_audio()) {
        let mut clip = original.clone();
        if let Some((_, right)) = split_at(&clip, range.start, &mut snapshot, time) {
            clip = right;
        }
        if let Some((left, _)) = split_at(&clip, range.end, &mut snapshot, time) {
            clip = left;
        }
        clip.id = snapshot.new_clip_id();
        copy_fragment_effects(session, &mut snapshot, original.id, clip.id);
        clips.push(clip);
    }
    // Retain the original layer order, including overlapping clips on either playlist.
    snapshot.track_mut(id)?.playlist_mut()?.clips = clips;
    Some(snapshot)
}

fn copy_fragment_effects(original: &Session, snapshot: &mut Session, from: ClipId, to: ClipId) {
    let prefix = format!("clip_fx.{}.", from.0);
    for (key, value) in original.edit.values.range(prefix.clone()..).take_while(|(key, _)| key.starts_with(&prefix)) {
        snapshot.edit.values.insert(format!("clip_fx.{}.{}", to.0, &key[prefix.len()..]), *value);
    }
    if original.edit.flag(&format!("clip_fx.bypass.{}", from.0)) {
        snapshot.edit.set_flag(&format!("clip_fx.bypass.{}", to.0), true);
    }
}

fn split_at(clip: &Clip, at: soundcraft_time::Samples, snapshot: &mut Session, time: TimeCtx<'_>) -> Option<(Clip, Clip)> {
    if at <= clip.start || at >= clip.end() {
        return None;
    }
    let (mut left, mut right) = split_clip(clip, at, snapshot.new_clip_id(), time)?;
    split_fades::preserve(clip, &mut left, &mut right);
    Some((left, right))
}

#[cfg(test)]
mod tests {
    use super::{Engine, Session, TrackKind, cycle, json};
    use soundcraft_model::{ChannelFormat, Clip, Fade, FileFormat, Playlist};
    use std::sync::Arc;

    fn render(session: &Session) -> Vec<f32> {
        let mut mixer = soundcraft_mix::MixEngine::new(session.sample_rate.hz() as f32, 400);
        let mut channels = vec![vec![0.0; 400]; 2];
        mixer.render(session, 0, 400, &mut channels);
        channels.remove(0)
    }

    #[test]
    fn range_audition_cycles_three_takes_and_restores_exact_original_boundaries() {
        let mut engine = Engine::default();
        let s = engine.session_mut();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Comp"));
        let unrelated = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Backing"));
        let mut make = |name, level, start, length| {
            let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![level; 500]] };
            let source = crate::io::add_source(s, name, audio, None, FileFormat::Wav);
            Clip::audio(s.new_clip_id(), name, source, 35, start, length)
        };
        let mut original = make("Original", 0.13, 0, 400);
        original.fade_in = Fade { len: 170, ..Fade::default() };
        original.fade_out = Fade { len: 180, ..Fade::default() };
        let a = make("Take A", 0.21, 10, 360);
        let b = make("Take B", -0.31, 20, 340);
        let c = make("Take C", 0.44, 30, 320);
        let away = make("Outside range", 0.88, 300, 100);
        let backing = make("Other track", 0.1, 0, 400);
        s.edit.values.insert(format!("clip_fx.{}.gain", a.id.0), 3.0);
        s.track_mut(unrelated).unwrap().playlists[0].clips.push(backing);
        let lane = s.track_mut(track).unwrap();
        lane.playlists[0].clips.push(original.clone());
        lane.playlists.extend([
            Playlist { name: a.name.clone(), clips: vec![a] },
            Playlist { name: away.name.clone(), clips: vec![away] },
            Playlist { name: b.name.clone(), clips: vec![b] },
            Playlist { name: c.name.clone(), clips: vec![c] },
        ]);
        let before = engine.session_arc();
        let base = render(&before);
        let range = 120..240;
        let parameters = |direction| json!({"track": track, "start": range.start, "end": range.end, "direction": direction});
        let mut heard = Vec::<f32>::new();
        for name in ["Take A", "Take B", "Take C"] {
            assert_eq!(cycle(&mut engine, &parameters("next")).unwrap()["name"], name);
            assert_eq!(engine.playlist_range_name(), Some(name));
            let snapshot = engine.playlist_range_playback().unwrap();
            assert_eq!(snapshot.track(track).unwrap().active_playlist, 0);
            assert_eq!(snapshot.track(unrelated), before.track(unrelated));
            if name == "Take A" {
                let fragment = snapshot.track(track).unwrap().clips().iter().find(|clip| clip.start == range.start).unwrap();
                assert_eq!(snapshot.edit.values[&format!("clip_fx.{}.gain", fragment.id.0)], 3.0);
            }
            let audible = render(&snapshot);
            let max_outside_error = base
                .iter()
                .zip(&audible)
                .enumerate()
                .filter(|(sample, _)| !range.contains(&(*sample as i64)))
                .map(|(_, (expected, actual))| (actual - expected).abs())
                .fold(0.0_f32, f32::max);
            // The mixer interpolates fade gain per block, so a clipped edge can shift its
            // interpolation steps. The original curve is kept within one thousandth of PCM scale.
            assert!(max_outside_error < 0.001, "the original outside the selection changed by {max_outside_error}");
            let middle = audible[180];
            assert!((middle - base[180]).abs() > 0.04);
            assert!(heard.iter().all(|value| (value - middle).abs() > 0.04));
            heard.push(middle);
        }
        assert_eq!(cycle(&mut engine, &parameters("next")).unwrap()["original"], true);
        assert!(engine.playlist_range_playback().is_none());
        assert!(Arc::ptr_eq(&before, &engine.session_arc()));
        assert_eq!(engine.session().track(track).unwrap().clips(), &[original]);
        assert_eq!(render(engine.session()), base);
        assert!(engine.undo_history().is_empty());

        assert_eq!(cycle(&mut engine, &parameters("previous")).unwrap()["name"], "Take C");
        assert_eq!(cycle(&mut engine, &parameters("previous")).unwrap()["name"], "Take B");
        engine.session_mut().edit.selection = soundcraft_time::Range::point(200);
        assert!(engine.playlist_range_playback().is_none());
    }
}
