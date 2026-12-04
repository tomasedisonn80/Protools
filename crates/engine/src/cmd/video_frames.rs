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

fn snap_frame(e: &mut Engine, s: &Session, track: &Track, at: Samples, fallback: Option<SourceId>) -> Samples {
    let picture = track.clips().iter().find(|clip| clip.is_video() && clip.start <= at && at <= clip.end());
    if let Some(clip) = picture
        && let ClipContent::Video { source, offset } = clip.content
        && let Some(timing) = timing(e, s, source)
    {
        let origin = clip.start.saturating_sub(offset);
        let secs = at.saturating_sub(origin) as f64 / s.sample_rate.as_f64();
        return origin.saturating_add(s.sample_rate.samples(timing.schedule.nearest_boundary(secs))).clamp(0, MAX_POSITION);
    }
    let source = fallback.or_else(|| {
        track
            .clips()
            .iter()
            .filter(|clip| clip.is_video())
            .min_by_key(|clip| at.abs_diff(clip.start).min(at.abs_diff(clip.end())))
            .and_then(|clip| clip.video_source())
    });
    let Some(rate) = source.and_then(|source| timing(e, s, source)).map(|timing| timing.nominal_rate).filter(|rate| *rate > 0.0) else { return at };
    let frame = (at as f64 / s.sample_rate.as_f64() * rate).round();
    s.sample_rate.samples(frame / rate).clamp(0, MAX_POSITION)
}

/// Selections covering audio retain their original sample endpoints.
pub(super) fn snap_picture_range(e: &mut Engine, s: &Session, range: Range, tracks: &[TrackId], origin: Option<TrackId>) -> Range {
    if range.is_empty() || !tracks.iter().all(|id| s.track(*id).is_some_and(|track| track.kind == TrackKind::Video)) {
        return range;
    }
    let Some(track) = origin.filter(|id| tracks.contains(id)).or_else(|| tracks.first().copied()).and_then(|id| s.track(id)) else {
        return range;
    };
    Range::new(snap_frame(e, s, track, range.start, None), snap_frame(e, s, track, range.end, None))
}

/// Align a regular picture paste at its first occupied frame. Mixed audio and picture pastes
/// share their original insertion point until they can report a common alignment correction.
pub(super) fn snap_picture_paste(e: &mut Engine, s: &Session, tracks: &[TrackId], clipboard: &crate::Clipboard, at: Samples) -> Samples {
    if !tracks.iter().all(|id| s.track(*id).is_some_and(|track| track.kind == TrackKind::Video)) {
        return at;
    }
    let first = (0..tracks.len())
        .filter_map(|i| {
            let track = s.track(tracks[i])?;
            let clip =
                clipboard.tracks.get(i % clipboard.tracks.len().max(1))?.iter().filter(|clip| clip.is_video()).min_by_key(|clip| clip.start)?;
            Some((track, clip))
        })
        .min_by_key(|(_, clip)| clip.start);
    let Some((track, clip)) = first else { return at };
    snap_frame(e, s, track, at.saturating_add(clip.start), clip.video_source()).saturating_sub(clip.start).max(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use soundcraft_model::{ChannelFormat, Clip};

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
