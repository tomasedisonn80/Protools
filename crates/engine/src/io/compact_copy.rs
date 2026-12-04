//! Compact a detached session snapshot into contiguous audio slices with trim handles.

use std::collections::{BTreeMap, BTreeSet};

use soundcraft_model::source_timestamp::{set_source_user_timestamp, source_user_timestamp};
use soundcraft_model::{ClipContent, ClipId, Source, SourceId};
use soundcraft_time::MAX_POSITION;

use super::{Arc, AudioBuffer, EngineError, Range, Result, Samples, Session, SourceAudio, field_recorder, native_source, split_source};

#[derive(Default)]
pub(super) struct Compaction {
    pub(super) rebuilt_audio: BTreeSet<SourceId>,
    pub(super) sources_compacted: usize,
    pub(super) source_frames_removed: u64,
}

struct SourceSlice {
    range: Range,
    clips: Vec<ClipId>,
}

/// Each contiguous portion is its own file. Keeping disjoint portions apart means trimming
/// beyond a handle cannot unexpectedly bring an unrelated piece of the recording into view.
pub(super) fn compact(session: &mut Session, handles: Samples) -> Result<Compaction> {
    let (protected, mut uses) = source_uses(session, handles);
    let mut report = Compaction::default();
    let mut remapped_clips = BTreeMap::new();
    let mut remapped_sources = BTreeMap::new();
    for source in std::mem::take(&mut session.sources) {
        if protected.contains(&source.id) {
            session.sources.push(source);
            continue;
        }
        let Some(windows) = uses.remove(&source.id) else {
            super::range_copy::forget_audio_source(session, source.id);
            remapped_sources.insert(source.id, Vec::new());
            report.source_frames_removed = report.source_frames_removed.saturating_add(source.frames);
            continue;
        };
        let slices = merge_windows(windows);
        let timestamp = source_user_timestamp(session, source.id);
        let frames_kept = slices.iter().map(|slice| slice.range.len() as u64).sum::<u64>();
        let audio = session.pool.get(source.id).cloned().ok_or_else(|| EngineError::Io(format!("{}: audio is offline", source.name)))?;
        if frames_kept >= source.frames || audio.frames() as u64 != source.frames || !valid_timestamps(&source, timestamp, &slices) {
            session.sources.push(source);
            continue;
        }
        let split_paths = split_source::channel_paths(session, &source);
        native_source::remove(session, source.id);
        if session.next_id.max(1).checked_add(slices.len().saturating_sub(1) as u64).is_none_or(|next| next == u64::MAX) {
            return Err(EngineError::Io("The session has no available audio source IDs".into()));
        }
        let mut ids = Vec::with_capacity(slices.len());
        for (index, slice) in slices.into_iter().enumerate() {
            let id = if index == 0 { source.id } else { SourceId(session.alloc()) };
            insert_slice(session, &source, id, &audio, slice.range, timestamp);
            if let Some(paths) = &split_paths {
                split_source::set_paths(session, id, paths)?;
            }
            remapped_clips.extend(slice.clips.into_iter().map(|clip| (clip, (id, slice.range.start))));
            ids.push(id);
            report.rebuilt_audio.insert(id);
        }
        remapped_sources.insert(source.id, ids);
        report.sources_compacted += 1;
        report.source_frames_removed = report.source_frames_removed.saturating_add(source.frames - frames_kept);
    }
    for clip in session.tracks.iter_mut().flat_map(|track| &mut track.playlists).flat_map(|playlist| &mut playlist.clips) {
        if let (Some(&(id, start)), ClipContent::Audio { source, offset }) = (remapped_clips.get(&clip.id), &mut clip.content) {
            *source = id;
            *offset -= start;
        }
    }
    session.edit.selected_sources = std::mem::take(&mut session.edit.selected_sources)
        .into_iter()
        .flat_map(|id| remapped_sources.remove(&id).unwrap_or_else(|| vec![id]))
        .collect();
    Ok(report)
}

type SourceWindows = BTreeMap<SourceId, Vec<(ClipId, Range)>>;

fn source_uses(session: &Session, handles: Samples) -> (BTreeSet<SourceId>, SourceWindows) {
    // Samplers and room tone use their source independently of timeline clips. Keep field
    // recordings available for matching and conforming edits elsewhere in the working copy.
    let mut protected: BTreeSet<_> = session
        .tracks
        .iter()
        .filter_map(|track| track.instrument.as_ref())
        .flat_map(soundcraft_model::drum_samples::instrument_sources)
        .chain(session.tracks.iter().flat_map(|track| track.mixer.inserts.iter().flatten().filter_map(|insert| insert.sample)))
        .chain(soundcraft_model::freeze::caches(&session.edit).map(|(_, cache)| cache.source))
        .chain(crate::captured_clips::sources(session))
        .chain(crate::clip_group_file::reusable_sources(session))
        .chain(crate::cmd::trimmed_group_sources(session))
        .chain(session.room_tone.iter().map(|tone| tone.source))
        .chain(session.sources.iter().filter(|source| field_recorder::metadata_record(session, source.id).is_some()).map(|source| source.id))
        .collect();
    let mut uses = SourceWindows::new();
    for clip in session.all_clips() {
        let ClipContent::Audio { source, offset } = clip.content else { continue };
        let original = crate::cmd::warp_original(session, clip.id).map(|(id, _, _)| id);
        let restore_sources = [
            original,
            crate::cmd::pitch_correction_original(session, clip),
            crate::cmd::loop_fade_original(session, source),
            crate::cmd::loop_template_source(session, clip.id),
        ];
        if restore_sources.iter().any(Option::is_some) {
            protected.insert(source);
            protected.extend(restore_sources.into_iter().flatten());
        }
        if let Some(range) = clip_window(session, clip, source, offset, handles) {
            uses.entry(source).or_default().push((clip.id, range));
        } else {
            protected.insert(source);
        }
    }
    (protected, uses)
}

fn clip_window(session: &Session, clip: &soundcraft_model::Clip, source: SourceId, offset: Samples, handles: Samples) -> Option<Range> {
    // Leave live varispeed media intact so interpolation uses the exact same source coordinates.
    let stretch = clip.stretch;
    if stretch.is_finite() && stretch > 0.0 && (stretch - 1.0).abs() >= 1e-9 {
        return None;
    }
    let frames = session.pool.get(source)?.frames() as Samples;
    let end = offset.checked_add(clip.length)?;
    (offset >= 0 && offset < end && end <= frames).then(|| Range::new(offset.saturating_sub(handles).max(0), end.saturating_add(handles).min(frames)))
}

fn merge_windows(mut windows: Vec<(ClipId, Range)>) -> Vec<SourceSlice> {
    windows.sort_unstable_by_key(|(clip, range)| (range.start, range.end, *clip));
    let mut slices: Vec<SourceSlice> = Vec::new();
    for (clip, range) in windows {
        if let Some(slice) = slices.last_mut().filter(|slice| range.start <= slice.range.end) {
            slice.range.end = slice.range.end.max(range.end);
            slice.clips.push(clip);
        } else {
            slices.push(SourceSlice { range, clips: vec![clip] });
        }
    }
    slices
}

fn valid_timestamps(source: &Source, timestamp: Option<Samples>, slices: &[SourceSlice]) -> bool {
    let last_start = slices.last().map_or(0, |slice| slice.range.start);
    source.time_reference.checked_add(last_start as u64).is_some() && timestamp.is_none_or(|value| value.saturating_add(last_start) <= MAX_POSITION)
}

fn insert_slice(session: &mut Session, source: &Source, id: SourceId, audio: &SourceAudio, range: Range, timestamp: Option<Samples>) {
    let channels = audio.buffer.channels.iter().map(|channel| channel[range.start as usize..range.end as usize].to_vec()).collect();
    session.pool.insert(id, Arc::new(SourceAudio::new(AudioBuffer { sample_rate: audio.buffer.sample_rate, channels })));
    let mut entry = source.clone();
    entry.id = id;
    entry.frames = range.len() as u64;
    entry.sample_rate = audio.buffer.sample_rate;
    if entry.time_reference != 0 {
        entry.time_reference += range.start as u64;
    }
    entry.unsaved = true;
    session.sources.push(entry);
    set_source_user_timestamp(session, id, timestamp.map(|value| value + range.start));
}
