//! Replace fade and overlap intervals in the outgoing timeline with linked PCM. Outside those
//! intervals the edit continues to reference its original source and source offset.

use super::{
    bad,
    export::{MAX_EXPORT_CLIPS, MAX_EXPORT_SAMPLES},
};
use crate::Result;
use craft_audio::AudioBuffer;
use soundcraft_model::{Clip, FileFormat, Session, Track, TrackId, TrackKind};
use soundcraft_time::Range;

pub(super) fn prepare(session: &Session, selected: &[TrackId], selection: Range) -> Result<(Session, usize)> {
    let mut output = session.clone();
    let mut count = 0;
    let mut samples = 0_u64;
    for track in session.tracks.iter().filter(|track| track.kind == TrackKind::Audio && selected.contains(&track.id)) {
        if track.clips().len() > MAX_EXPORT_CLIPS {
            return Err(bad("Too many clips to render AAF fades"));
        }
        let intervals = export_intervals(track, selection);
        if intervals.is_empty() {
            continue;
        }
        if !matches!(track.channels(), 1 | 2) {
            return Err(bad("AAF fade rendering supports mono and stereo tracks"));
        }
        let mut clips = linked_clips(session, track, selection, &intervals)?;
        for interval in intervals {
            samples = samples.saturating_add(interval.len() as u64 * track.channels() as u64);
            if samples > MAX_EXPORT_SAMPLES {
                return Err(bad("Rendered AAF fades exceed the linked audio size limit"));
            }
            count += 1;
            let channels = soundcraft_mix::render_clips(session, track.id, interval);
            if channels.len() != track.channels() || channels.iter().any(|channel| channel.len() as i64 != interval.len()) {
                return Err(bad("The AAF fade render did not cover the complete edit"));
            }
            let name = format!("{} Fade {count}", track.name);
            let buffer = AudioBuffer { sample_rate: session.sample_rate.hz(), channels };
            let source = crate::io::add_source(&mut output, &name, buffer, None, FileFormat::Wav);
            clips.push(Clip::audio(output.new_clip_id(), name, source, 0, interval.start, interval.len()));
        }
        clips.sort_by_key(|clip| clip.start);
        let playlist = output.track_mut(track.id).and_then(Track::playlist_mut).ok_or_else(|| bad("The AAF export track has no active playlist"))?;
        playlist.clips = clips;
    }
    Ok((output, count))
}

fn included(clip: &Clip, selection: Range) -> Option<Range> {
    if clip.muted {
        return None;
    }
    if selection.is_empty() { Some(clip.range()) } else { clip.range().intersect(&selection) }
}

fn export_intervals(track: &Track, selection: Range) -> Vec<Range> {
    let mut clips = track.clips().iter().filter_map(|clip| included(clip, selection).map(|range| (clip, range))).collect::<Vec<_>>();
    clips.sort_by_key(|(_, range)| range.start);
    let mut all = Vec::new();
    let mut last_end = i64::MIN;
    for (clip, range) in clips {
        if range.start < last_end {
            all.push(Range { start: range.start, end: range.end.min(last_end) });
        }
        last_end = last_end.max(range.end);
        let fade_in = Range { start: clip.start, end: clip.start.saturating_add(clip.fade_in.len.max(0)) };
        let fade_out = Range { start: clip.end().saturating_sub(clip.fade_out.len.max(0)), end: clip.end() };
        all.extend([fade_in, fade_out].into_iter().filter_map(|fade| range.intersect(&fade)));
    }
    all.sort_by_key(|range| range.start);
    let mut merged: Vec<Range> = Vec::new();
    for range in all {
        if let Some(last) = merged.last_mut()
            && range.start <= last.end
        {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    merged
}

fn linked_clips(session: &Session, track: &Track, selection: Range, intervals: &[Range]) -> Result<Vec<Clip>> {
    let mut output = Vec::new();
    for clip in track.clips() {
        let Some(range) = included(clip, selection) else { continue };
        let source = clip.source().ok_or_else(|| bad(format!("Clip has no audio source: {}", clip.name)))?;
        let first = intervals.partition_point(|interval| interval.end <= range.start);
        let intervals = &intervals[first..];
        if intervals.first().is_none_or(|interval| interval.start >= range.end) {
            output.push(clip.clone());
            continue;
        }
        validate_render_input(session, track, clip, source, range)?;
        let mut cursor = range.start;
        for interval in intervals.iter().take_while(|interval| interval.start < range.end) {
            if cursor < interval.start {
                output.push(linked_fragment(clip, source, Range { start: cursor, end: interval.start }));
            }
            cursor = interval.end;
        }
        if cursor < range.end {
            output.push(linked_fragment(clip, source, Range { start: cursor, end: range.end }));
        }
    }
    Ok(output)
}

fn validate_render_input(session: &Session, track: &Track, clip: &Clip, id: soundcraft_model::SourceId, range: Range) -> Result<()> {
    let audio = session.pool.get(id).ok_or_else(|| bad(format!("Audio is offline: {}", clip.name)))?;
    let effect = soundcraft_mix::clip_effects_status(session, clip.id);
    let active_effect = !effect.bypassed
        && (effect.input_inverted || effect.input_trim || effect.input_cuts || (effect.eq && !effect.eq_bypassed) || effect.dynamics || effect.gain);
    if (!clip.gain_env.is_empty() && !soundcraft_model::clip_gain::bypassed(&session.edit, clip.id)) || active_effect {
        return Err(bad(format!("Remove clip gain envelopes and effects from {} before rendering fades for AAF", clip.name)));
    }
    if clip.stretch != 1.0 {
        return Err(bad(format!("Render the time stretch on {} before exporting its fades to AAF", clip.name)));
    }
    if audio.buffer.channels.len() != track.channels() || audio.buffer.sample_rate != session.sample_rate.hz() {
        return Err(bad(format!("AAF export requires matching source and track channels at the session rate: {}", clip.name)));
    }
    let first = clip.source_offset().saturating_add(range.start.saturating_sub(clip.start));
    if first < 0 || first.saturating_add(range.len()) as u64 > audio.frames() as u64 {
        return Err(bad(format!("AAF clip extends outside its source: {}", clip.name)));
    }
    Ok(())
}

fn linked_fragment(clip: &Clip, source: soundcraft_model::SourceId, range: Range) -> Clip {
    let offset = clip.source_offset().saturating_add(range.start.saturating_sub(clip.start));
    let mut linked = Clip::audio(clip.id, clip.name.clone(), source, offset, range.start, range.len());
    linked.gain_db = clip.gain_db;
    linked
}
