//! Source-frame alignment for picture selections and ordinary pastes.

use crate::Engine;
use soundcraft_model::{ClipContent, Session, SourceId, Track, TrackId, TrackKind};
use soundcraft_time::{MAX_POSITION, Range, Samples};

fn timing(e: &mut Engine, s: &Session, source: SourceId) -> Option<crate::io::VideoTiming> {
    let movie = s.video(source).filter(|movie| movie.offline.is_none())?;
    if let Some((_, _, timing)) = e.video_timing.iter().find(|(id, path, _)| *id == source && *path == movie.path) {
        return Some(timing.clone());
    }
    let timing = crate::io::video_timing(&movie.path).ok()?;
    if e.video_timing.len() >= 8 {
        e.video_timing.remove(0);
    }
    e.video_timing.push((source, movie.path.clone(), timing.clone()));
    Some(timing)
}

fn snap_frame(e: &mut Engine, s: &Session, track: &Track, at: Samples, fallback: Option<SourceId>) -> Option<Samples> {
    let picture = track.clips().iter().find(|clip| clip.is_video() && clip.start <= at && at <= clip.end());
    if let Some(clip) = picture
        && let ClipContent::Video { source, offset } = clip.content
        && let Some(timing) = timing(e, s, source)
    {
        let origin = clip.start.saturating_sub(offset);
        let secs = at.saturating_sub(origin) as f64 / s.sample_rate.as_f64();
        return Some(origin.saturating_add(s.sample_rate.samples(timing.schedule.nearest_boundary(secs))).clamp(0, MAX_POSITION));
    }
    let source = fallback.or_else(|| {
        track
            .clips()
            .iter()
            .filter(|clip| clip.is_video())
            .min_by_key(|clip| at.abs_diff(clip.start).min(at.abs_diff(clip.end())))
            .and_then(|clip| clip.video_source())
    });
    let rate = source.and_then(|source| timing(e, s, source)).map(|timing| timing.nominal_rate).filter(|rate| *rate > 0.0)?;
    let frame = (at as f64 / s.sample_rate.as_f64() * rate).round();
    Some(s.sample_rate.samples(frame / rate).clamp(0, MAX_POSITION))
}

/// Selections covering audio retain their original sample endpoints.
pub(super) fn snap_picture_range(e: &mut Engine, s: &Session, range: Range, tracks: &[TrackId], origin: Option<TrackId>) -> Range {
    if range.is_empty() || !tracks.iter().all(|id| s.track(*id).is_some_and(|track| track.kind == TrackKind::Video)) {
        return range;
    }
    let Some(track) = origin.filter(|id| tracks.contains(id)).or_else(|| tracks.first().copied()).and_then(|id| s.track(id)) else {
        return range;
    };
    Range::new(snap_frame(e, s, track, range.start, None).unwrap_or(range.start), snap_frame(e, s, track, range.end, None).unwrap_or(range.end))
}

/// For a mixed paste, check every clipboard lane before changing the timeline. The normal paste
/// loop may otherwise discard or repeat lanes when the destination count differs.
pub(super) fn validate_mixed_paste(s: &Session, tracks: &[TrackId], clipboard: &crate::Clipboard) -> crate::Result<bool> {
    let mut clips = clipboard.tracks.iter().flatten();
    if !clips.clone().any(|clip| clip.is_video()) || !clips.any(|clip| clip.is_audio()) {
        return Ok(false);
    }
    let bad = |message| super::bad("edit.paste", message);
    if tracks.len() != clipboard.tracks.len() {
        return Err(bad("select one matching destination track for each copied lane to keep audio and picture together"));
    }
    for (&id, clips) in tracks.iter().zip(&clipboard.tracks) {
        let track = s.track(id).ok_or_else(|| bad("a destination track is unavailable"))?;
        if !clips.is_empty()
            && (track.playlist().is_none()
                || clips.iter().any(|clip| match clip.content {
                    ClipContent::Audio { .. } => track.kind != TrackKind::Audio,
                    ClipContent::Midi { .. } => !track.kind.is_midi(),
                    ClipContent::Video { .. } => track.kind != TrackKind::Video,
                }))
        {
            return Err(bad("the destination tracks must match the copied audio, MIDI and picture lanes"));
        }
    }
    Ok(true)
}

/// Align at the first occupied picture frame and keep the clipboard's leading space.
pub(super) fn snap_picture_paste(e: &mut Engine, s: &Session, tracks: &[TrackId], clipboard: &crate::Clipboard, at: Samples) -> Option<Samples> {
    let (track, clip) = tracks
        .iter()
        .enumerate()
        .filter_map(|(i, &id)| {
            let track = s.track(id).filter(|track| track.kind == TrackKind::Video)?;
            let clip =
                clipboard.tracks.get(i % clipboard.tracks.len().max(1))?.iter().filter(|clip| clip.is_video()).min_by_key(|clip| clip.start)?;
            Some((track, clip))
        })
        .min_by_key(|(_, clip)| clip.start)?;
    Some(snap_frame(e, s, track, at.saturating_add(clip.start), clip.video_source())?.saturating_sub(clip.start))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use soundcraft_model::{ChannelFormat, Clip};

    #[test]
    fn mixed_paste_reports_one_shift_for_picture_and_reference_audio_and_refuses_incomplete_edits() {
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let movie = Fixture(std::env::temp_dir().join(format!("sc-synced-picture-paste-{}.mov", std::process::id())));
        std::fs::write(&movie.0, soundcraft_video::synth::mjpeg_mov(4).unwrap()).unwrap();
        let mut e = Engine::default();
        let result = e.execute("file.import_video", &json!({"path":movie.0,"at":9_600,"import_audio":false})).unwrap();
        let picture = TrackId(result["video"]["track"].as_u64().unwrap());
        let s = e.session_mut();
        let audio = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Reference"));
        let mut signal = vec![0.0; 3_200];
        signal[321] = 0.9;
        let source = crate::io::add_source(
            s,
            "Reference",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![signal] },
            None,
            soundcraft_model::FileFormat::Wav,
        );
        let id = s.new_clip_id();
        crate::edit::place_clip(s, audio, Clip::audio(id, "Reference", source, 0, 11_013, 3_200));
        e.execute("edit.copy", &json!({"tracks":[picture,audio],"start":8_000,"end":28_800})).unwrap();
        let before = e.session().tracks.clone();
        let clipboard = e.clipboard.clone();

        for wrong in [json!([picture]), json!([audio, picture])] {
            assert!(e.execute("edit.paste", &json!({"tracks":wrong,"at":48_300})).is_err());
            assert_eq!(e.session().tracks, before);
            assert_eq!(e.clipboard, clipboard);
        }

        let report = e.execute("edit.paste", &json!({"tracks":[picture,audio],"at":48_300})).unwrap();
        let shift = &report["frame_alignment"];
        assert_eq!(shift["requested_at"], 48_300);
        assert_eq!(shift["at"], 46_400);
        assert_eq!(shift["shift_samples"], -1_900);
        assert_eq!(shift["audio_shift_samples"], shift["shift_samples"]);
        let pasted_picture = &e.session().track(picture).unwrap().clips()[1];
        let pasted_audio = &e.session().track(audio).unwrap().clips()[1];
        assert_eq!(pasted_picture.start, 48_000);
        assert_eq!(pasted_picture.length, 19_200);
        assert_eq!(pasted_audio.start + 321 - pasted_picture.start, 11_013 + 321 - 9_600);
        assert_eq!(pasted_audio.source(), Some(source));
        e.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(e.session().tracks, before);

        let s = e.session_mut();
        let id = s.new_clip_id();
        let mut locked = Clip::audio(id, "Locked", source, 0, 50_000, 800);
        locked.edit_locked = true;
        crate::edit::place_clip(s, audio, locked);
        e.execute("edit.mode", &json!({"mode":"shuffle"})).unwrap();
        let before = e.session().tracks.clone();
        assert!(e.execute("edit.paste", &json!({"tracks":[picture,audio],"at":48_300})).is_err());
        assert_eq!(e.session().tracks, before, "a refusal on the second lane restores the picture lane");
        assert_eq!(e.clipboard, clipboard);
    }

    #[test]
    fn picture_selection_and_paste_use_frames_while_audio_remains_sample_precise() {
        use soundcraft_video::isobmff::{Brand, Mp4Writer, TrackConfig, WriteSample, WriterOptions, open};
        use std::io::Cursor;

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let movie = Fixture(std::env::temp_dir().join(format!("sc-variable-picture-grid-{}.mov", std::process::id())));
        // Remux SoundCraft's own pictures with unequal intervals, including a 250 ms boundary
        // that a nominal 10 fps grid would round to 200 ms or 300 ms.
        let original = soundcraft_video::synth::mjpeg_mov(4).unwrap();
        let index = open(&original).unwrap();
        let mut mux = Mp4Writer::new(Cursor::new(Vec::new()), WriterOptions::new(Brand::Mov)).unwrap();
        let track = mux.add_track(TrackConfig::new(index.tracks[0].entries[0].clone(), 1000)).unwrap();
        for (i, duration) in [100, 150, 50, 100].into_iter().enumerate() {
            let data = index.read_sample(&original, 0, i).unwrap();
            mux.write_sample(track, WriteSample { data: &data, duration, composition_offset: 0, is_sync: true }).unwrap();
        }
        std::fs::write(&movie.0, mux.finish().unwrap().into_inner()).unwrap();
        let mut e = Engine::default();
        let at = 96_000;
        let result = e.execute("file.import_video", &json!({"path":movie.0,"at":at,"import_audio":false})).unwrap();
        let picture = soundcraft_model::TrackId(result["video"]["track"].as_u64().unwrap());

        e.execute("edit.select", &json!({"track":picture,"start":at+6_000,"end":at+11_000})).unwrap();
        assert_eq!(e.session().edit.selection, soundcraft_time::Range::new(at + 4_800, at + 12_000));
        e.execute("edit.copy", &json!({})).unwrap();
        e.execute("edit.paste", &json!({"at":145_123})).unwrap();
        let pasted = &e.session().track(picture).unwrap().clips()[1];
        assert_eq!((pasted.start, pasted.source_offset(), pasted.length), (144_000, 4_800, 7_200));

        let s = e.session_mut();
        let audio_track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
        let source = crate::io::add_source(
            s,
            "Dialogue",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.2; 20_000]] },
            None,
            soundcraft_model::FileFormat::Wav,
        );
        let id = s.new_clip_id();
        crate::edit::place_clip(s, audio_track, Clip::audio(id, "Dialogue", source, 0, 0, 20_000));
        e.execute("edit.select", &json!({"track":audio_track,"start":6_137,"end":11_021})).unwrap();
        assert_eq!(e.session().edit.selection, soundcraft_time::Range::new(6_137, 11_021));
        e.execute("edit.copy", &json!({})).unwrap();
        e.execute("edit.paste", &json!({"at":145_123})).unwrap();
        let pasted = &e.session().track(audio_track).unwrap().clips()[1];
        assert_eq!((pasted.start, pasted.source_offset(), pasted.length), (145_123, 6_137, 4_884));
    }
}
